### 方向 2.9 Watch 原生语义快照消费者边界（2026-12-27）

#### 结论

本轮没有增加 Watch 原生消费者：Watch 产品没有可用的语义查询会话，且产品契约明确排除 `bin/berry-launcher`。保持 no-consumer 边界比在表盘里引入 collector、分配、轮询、电话/桌面缓冲或新 ABI 更符合低内存约束。`berry-ui::Ui::dump_watch_a11y_snapshot` 的 bounded caller-buffer 合同仍在宿主侧有效，但本轮没有把它冒充成来宾语义回执。

#### 本次实际执行的验收命令

所有构建均在 `CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER=` 下串行执行；本次复验构建前 `df -h .` 观察到 `70Gi` 可用空间。

```sh
python3 -B tools/test-watch-semantic-budget.py --self-test
python3 -B tools/test-watch-semantic-budget.py --output out/logs/watch-semantic-budget/host-receipt.json
cargo nextest run --locked --offline --manifest-path user/berry-ui/Cargo.toml \
  --target "$(rustc --print host-tuple)" --test watch_semantic_budget
cargo nextest run --locked --offline --manifest-path user/berry-guiproto/Cargo.toml \
  --target "$(rustc --print host-tuple)" --lib tree_query
python3 -B tools/test-treeq-wire.py
python3 -B tools/test-watch-shell.py --self-test
python3 -B tools/test-watch-shell.py --strict
python3 -B tools/test-watch-cpio-package.py --self-test
just image-product qemu-virt-watch
python3 -B tools/smoke-form-ready-matrix.py --forms watch --output out/logs/watch-form --timeout 180
just verify-product-image qemu-virt-watch
python3 -B tools/check-svcmgr-budget.py \
  --elf user/cargo-target/aarch64-unknown-none/release/svcmgr \
  --flat kernel/src/userbins/svcmgr.bin
python3 -B tools/docs-audit.py --self-test
python3 -B tools/docs-audit.py --check
python3 tools/selftest_guard.py --selftest && python3 tools/selftest_guard.py
python3 tools/gui_guard.py --self-test && python3 tools/gui_guard.py && python3 tools/gui_guard.py --edge
python3 tools/testhost_wiring_guard.py --check && python3 tools/testhost_wiring_guard.py --selftest
python3 -B tools/check-berry-naming.py --self-test && python3 -B tools/check-berry-naming.py
python3 tools/writable_globals.py --selftest && python3 tools/writable_globals.py --check
python3 -B tools/libc_surface.py --check && python3 -B tools/libc_surface.py --selftest
python3 -B tools/gen_abi.py --selftest && python3 -B tools/gen_abi.py --check
python3 tools/check-workspace-locks.py --offline
python3 -B tools/test-product-image-dispatch.py
for f in $(git ls-files '*.sh'); do bash -n "$f"; done
just --dry-run image-product qemu-virt-watch
```

随后按中断前草稿原样执行了同盘 Python EFI/pflash 交互段（192 MiB、AAVMF/pflash、TCG、`-net none`、无 `GUI8.SMK`），并实际发送：
`sysinfo`、`berryctl tree-query 3 103`、`156`、`208`、`260`、`berryctl ready`、`exit`。

#### 观察到的回执

- **宿主预算合同：PASS（PROVEN(host)）**。`test-watch-semantic-budget.py --self-test` 为 20 个 mutation/boundary 检查；receipt `berry.watch-semantic-budget.v1` 的 `max_records=4`、`record_bytes=52`、`max_wire_bytes=208`、`caller_buffers_bytes=512`，并明确 `caller_buffered=true`、`capability_gated=true`、`resident_collector=false`、`screen_off_polling=0`、`truncation=REJECT_WHOLE_OPERATION`。receipt SHA-256=`0b6d05ee5bf55e01d72104943f10fef550afe75fdd3bb31a8f9d38db11450372`。
- **宿主 Rust：PASS**。`watch_semantic_budget` 为 4/4；`tree_query` 为 12/12（129 skipped）；`test-treeq-wire.py` 为 12/12。under/at/over budget、能力拒绝、`screen_off` 拒绝和输出哨兵保持由宿主测试覆盖，未把这些测试写成客机回执。
- **Watch shell/package：PASS**。shell self-test 为 14 个装配/入口/标记/电源变异 + 12 个堆档变异；strict receipt 为 1 MiB 静态预算、`dynamic_heap_cap_bytes=0`、`off_hz=0`、`heap_budget_gap=false`。CPIO self-test 的 14 个变异全部拒绝；同盘检查确认两个归档均 `forbidden_absent=true`、没有 `etc/tree-query`，`rootfs-watch.cpio` 为 11,644,928 B / 21 条目，盘内 `INITRD.BIN` 为 11,669,504 B / 24 条目，`berry-watch-shell` 字节数为 352,976。
- **产品镜像：PASS（仿真）**。`just image-product qemu-virt-watch`、`just verify-product-image qemu-virt-watch` 均通过；镜像 117,440,512 B（96 MiB + 16 MiB keymeta），SHA-256=`39b965925d0601df00c5b651d805fa0a2f52763170db228b397cf1ea98c54da2`；`rootfs-watch.cpio` SHA-256=`57647e9b1a6499f244c2115e3b38dd14f061e524c111caa93488ef62d2e86c44`。这些摘要是 commit-bound，观测于 squash 前的 WIP 树 `47c55dae8`；不变量为镜像 117,440,512 B、rootfs-watch 11,644,928 B、INITRD.BIN 11,669,504 B、归档 24 条目且 `forbidden_absent=true`。
- **真实 EFI/pflash 来宾靴：PASS(sim)**。本次复验直接启动同一镜像（AAVMF/pflash、TCG、192 MiB、`-net none`、无 `GUI8.SMK`）；serial SHA-256=`7d8e295eb311131828a07cce9aec65e18dd3bce27b725fb7030da56f1de91e9b`，`sysinfo` 观察到 `aarch64/qemu-virt/watch`，`READY_DIAG=DEGRADED`、`target=crown`、`cap=input:crown`、`launcher=absent`。串口实收 `watch-shell: presented seq=29 split=0`；watch-query log SHA-256=`7d8e295eb311131828a07cce9aec65e18dd3bce27b725fb7030da56f1de91e9b`。这些摘要是 commit-bound，观测于 squash 前的 WIP 树 `47c55dae8`；不变量为 READY_DIAG 行、`seq=29`、四条 `tree-query failed` 回 `bsh>`、无 `eco: tq`/`tree-query done`/`SEMTREE`/`LAUNCH ok`、`WATCHENTER`/`WATCHEXIT` 各 1、`WATCHHEAP` 0、`peak=48`、`dyn=0`。
- **来宾查询边界：PASS(sim)**。四条实际命令 `berryctl tree-query 3 {103,156,208,260}` 各得到恰一条 `berryctl: tree-query failed` 并回到 `bsh>`；没有 `eco: tq`、`berryctl: tree-query done`、`SEMTREE` 或 `LAUNCH ok`。这证明本次靴中没有可消费 TREE_QUERY 的来宾会话；它不证明语义快照内容。
- **svcmgr 正式 ARM64 预算：PASS**。`bss_end=210904`、`bss_headroom=2088 B`（高于 2048 B margin）、`flat_size=flat_max=212992 B`、`margin=2048 B`。

#### no-consumer 边界与未运行项

- `user/bins/bsh/src/watch_shell.rs` 仍是直接 MM:SS 光栅化到可复用帧 VMO；`FRAME_PRESENTED`/归还只证明呈现，不产 BerryUI 保留树、P0 条目或读树入口，退出循环后才发 `POWER_OFF`。
- `user/bins/svcmgr/src/tree_probe.rs` 的唯一 `tree_probe::provision()` 要求生产形、非 GUI-off、没有桌面键，并且 CPIO 中有 `etc/tree-query`；`products/qemu-virt-watch/product.toml` 明确 `forbidden = ["bin/berry-launcher"]`，本轮两个归档也实测没有 `etc/tree-query`。因此 Watch 没有现成的 tree-query consumer；没有添加 launcher、collector、分配或轮询。
- `user/bins/bsh/src/main.rs` 的 `command_gifts` 只给 `berryctl ready` 一次性启动快照，普通命令走 `fs_gifts()` 的 rootfs/fs 礼物；它不是 TREE_QUERY 传输通道。`user/bins/berryctl/src/main.rs` 的专用查询仍是 4096 B page，宿主测试钉住 40 × 52 B = 2080 B 的首尾容量；本轮未修改它，也未修改 P0/TREE_QUERY ABI 或 512 B caller-buffer 合同。
- `semantic_snapshot_guest=NOT_RUN(reason=watch product forbids bin/berry-launcher; existing TREE_QUERY session has no consumer)`。
- `runtime_guest=NOT_RUN(reason=watch product forbids bin/berry-launcher; existing TREE_QUERY session has no consumer)`。
- `guest_under_at_over_budget=NOT_RUN(reason=no watch-native snapshot caller exists; the four EFI tree-query probes fail before a projection path)`。
- `guest_screen_off_rejection=NOT_RUN(reason=no watch-native snapshot caller exists; POWER_OFF is issued only after the input loop exits and is not a resident queryable screen state)`。
- `hardware=NOT_PROVEN(reason=only QEMU/TCG EFI/pflash was observed; no real watch, crown, power, wakeup, or battery measurement)`。

#### 共用门禁结果

- `docs-audit --check`：PASS，settled `73/73`（core 62 + explicit 11），`index_files=208`、`rounds_files=58`、`ledger_files=56`；冻结 `docs/轮次实施记录.md` 未编辑。
- `selftest_guard`：PASS，self-test 35/0；扫描 291 件、0 豁免、0 漏接线。
- `gui_guard`：PASS，self-test 全绿；现役 GUI app 9/9；edge 8/8。
- `testhost_wiring_guard`：PASS，测试成员 140（已接线 138、带理由豁免 2）；selftest 6 腿全绿。
- 命名：PASS，self-test 拒绝 56 个变异；246 packages、21 bins、5 scopes，stale=0。
- writable globals：PASS，163 entries；self-test 全绿。
- `libc_surface`：PASS，rows=869；`gen_abi` self-test 69/0，check 为 NR v1 49 号五面一致。
- workspace locks：PASS，94 workspaces verified（`--offline`）。
- product dispatch：PASS，13 个测试全绿；tracked shell `bash -n`：PASS；`just --dry-run image-product qemu-virt-watch`：PASS。

边界保持：Watch 仍低内存、launcher-free、无 phone/desktop heap；本轮只交付可复核的宿主 bounded 合同和真实 Watch EFI no-consumer 证据，不宣称 Watch 来宾已经产生语义快照、真机功耗或硬件支持。
