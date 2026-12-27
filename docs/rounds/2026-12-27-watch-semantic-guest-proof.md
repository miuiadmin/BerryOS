### 方向 2.8 Watch 语义树低预算真靴证据（2026-12-27）

验收命令（先列）：

```sh
RUSTC_WRAPPER= CARGO_TARGET_DIR=cargo-target python3 -B tools/test-watch-semantic-budget.py --self-test
RUSTC_WRAPPER= CARGO_TARGET_DIR=cargo-target python3 -B tools/test-watch-semantic-budget.py --output out/logs/watch-semantic-budget/host-receipt.json
RUSTC_WRAPPER= CARGO_TARGET_DIR=cargo-target cargo nextest run --locked --offline \
  --manifest-path user/berry-ui/Cargo.toml \
  --target "$(rustc --print host-tuple)" --test watch_semantic_budget
RUSTC_WRAPPER= CARGO_TARGET_DIR=cargo-target just image-product qemu-virt-watch
RUSTC_WRAPPER= CARGO_TARGET_DIR=cargo-target just verify-product-image qemu-virt-watch
RUSTC_WRAPPER= CARGO_TARGET_DIR=cargo-target python3 -B tools/smoke-form-ready-matrix.py \
  --forms watch --output out/logs/watch-form --timeout 180
python3 -B tools/check-svcmgr-budget.py --elf user/cargo-target/aarch64-unknown-none/release/svcmgr \
  --flat kernel/src/userbins/svcmgr.bin
python3 -B tools/docs-audit.py --self-test && python3 -B tools/docs-audit.py --check
python3 tools/selftest_guard.py --selftest && python3 tools/selftest_guard.py
python3 tools/gui_guard.py --self-test && python3 tools/gui_guard.py && python3 tools/gui_guard.py --edge
python3 tools/testhost_wiring_guard.py --check && python3 tools/testhost_wiring_guard.py --selftest
python3 -B tools/check-berry-naming.py --self-test && python3 -B tools/check-berry-naming.py
python3 tools/writable_globals.py --selftest && python3 tools/writable_globals.py --check
python3 -B tools/libc_surface.py --check && python3 -B tools/libc_surface.py --selftest
python3 tools/gen_abi.py --selftest && python3 tools/gen_abi.py --check
python3 tools/check-workspace-locks.py --offline
RUSTC_WRAPPER= CARGO_TARGET_DIR=cargo-target python3 -B tools/test-product-image-dispatch.py
for f in $(git ls-files '*.sh'); do bash -n "$f"; done
just --dry-run image-product qemu-virt-watch
```

## 证据

- **P0/TREE_QUERY 合同保持**：沿用 `A11yRegion` 52 B、`berry.semantic-tree.v1` / TREE_QUERY v1，手表单次最多 4 条、wire 上限 208 B、调用方双缓冲合同 512 B；无 ABI 加号，未引入常驻 collector、截断或屏灭轮询。
- **宿主 `PROVEN`**：`test-watch-semantic-budget.py --self-test` 的 20 个 mutation/boundary 检查通过；`berry-ui::watch_semantic_budget` Rust 宿主测试 4/4 通过。0/3/4 条记录均成功，4 条为精确边界成功；第 5 条在投影前整次返回 `Budget`，输出哨兵逐字不变；能力缺席与 `screen_off=true` 均在投影前拒绝且输出不变；40 条桌面/手机 caller buffer 返回 `BufferTooLarge` 且输出不变。
- **宿主 receipt 字段**：`host_contract=PROVEN`、`runtime_guest=NOT_PROVEN`（2.7 旧回执的静态边界），`hardware=NOT_PROVEN`；本片真实来宾结果另列，未把宿主模型当作客机回执。
- **watch 低内存/包体**：watch 配方保留 `forbidden = ["bin/berry-launcher"]`；`rootfs-watch.cpio` 为 11,644,928 B、21 条目（14 ELF、4 符号链接），包体门禁 14 个变异全拒。watch-shell 合同为静态堆 1 MiB、dynamic heap cap=0、`POWER_OFF` 0 Hz，phone/desktop launcher、应用和回落字库均排除。
- **产品镜像**：`just image-product qemu-virt-watch` 与 `just verify-product-image qemu-virt-watch` 通过；镜像 117,440,512 B（96 MiB + 16 MiB keymeta），SHA-256=`ce7740ff65c4bab7a56935cc95a31fbf954c78360b4c5125d0d156732f385c8a`。
- **真实 ARM64 EFI/pflash 来宾靴**：`smoke-form-ready-matrix --forms watch` 以 AAVMF/pflash + QEMU/TCG 通过；receipt schema=`berry.form-ready-matrix.v1`，serial SHA-256=`6ee6b2359f6fd5703d212d051486c58763283fa546c89ded22792501253914bb`。`READY_DIAG=DEGRADED`，`target=crown`、`cap=input:crown`、`detail=unavailable`；required services 全部观察到，`launcher=absent`。来宾串口实收 `watch-shell: presented seq=29 split=0`、`bsh: WATCHENTER peak=48 dyn=0`，`sysinfo` 为 `aarch64/qemu-virt/watch`。
- **TREE_QUERY 来宾边界实测**：在同一 watch EFI/pflash 会话的 `bsh>` 输入 `berryctl tree-query 3 103`，串口回 `berryctl: tree-query failed` 并回到下一个 `bsh>`。没有 `eco: tq` 或 semantic snapshot 回执；watch 产品禁止 `bin/berry-launcher`，现有 TREE_QUERY session 没有消费者。因此：`guest_boot=PROVEN(sim)`；`semantic_snapshot_guest=NOT_RUN(reason=watch product forbids bin/berry-launcher; existing TREE_QUERY session has no consumer)`；`runtime_guest=NOT_RUN(reason=watch product forbids bin/berry-launcher; existing TREE_QUERY session has no consumer)`。该结果明确区分了 QEMU 启动证据和宿主 caller-buffer 证据，未向 watch 镜像加入 launcher。
- **svcmgr 正式预算**：`bss_end=210264`、`bss_headroom=2728 B`、`margin=2048 B`、`flat_size=flat_max=212992 B`；固定 pager 预算通过。

## 门禁与边界

- `docs-audit`、`selftest_guard`、`gui_guard`、`testhost_wiring_guard`、命名、writable globals、libc surface、`gen_abi`、workspace locks、product dispatch、tracked shell `bash -n`、watch just dry-run、watch shell/package、产品镜像复核均 `PASS`。
- 宿主构建首轮命中 sccache 临时目录缺席；使用 `RUSTC_WRAPPER=` 在同一 `CARGO_TARGET_DIR=cargo-target` 复跑，4/4 Rust 测试通过。该环境分歧未计入产品或来宾证据。
- `hardware=NOT_PROVEN`；真实硬件、表冠实机、功耗/唤醒计数、phone/desktop 堆运行时足迹均 `NOT_PROVEN`。来宾语义快照 caller-buffer legs 为 `NOT_RUN`，原因固定为 watch 产品的 launcher 禁止项与现有 TREE_QUERY consumer 缺席；未添加 ABI、未改变 512 B 合同。
