### 方向 2.11 Watch svcmgr 构建余量收口（2026-12-30）

本轮唯一源改动：`user/bins/svcmgr/src/main.rs`。Watch feature 对桌面专属 `APP_SLOTS_TBL` 做 cfg 裁剪；Watch 的 `run_rootfs_child`、`app_serve_list`、`app_serve_spawn` 保持服务路径，但使用空 app slice。没有裁掉 Watch 所需的 svcmgr 基座、watch-shell、READY_DIAG 或 query channel。

## 验收命令

```sh
RUSTC_WRAPPER= CARGO_TARGET_DIR=cargo-target just build-user-watch
RUSTC_WRAPPER= CARGO_TARGET_DIR=cargo-target just image-product qemu-virt-watch
RUSTC_WRAPPER= CARGO_TARGET_DIR=cargo-target just verify-product-image qemu-virt-watch
python3 -B tools/check-svcmgr-budget.py --self-test
python3 -B tools/check-svcmgr-budget.py --check --elf user/cargo-target/aarch64-unknown-none/release/svcmgr --flat kernel/src/userbins/svcmgr.bin
python3 -B tools/check-svcmgr-budget.py --check --elf user/cargo-target/watch/aarch64-unknown-none/release/svcmgr --flat kernel/src/userbins/svcmgr.bin
python3 tools/docs-audit.py --self-test && python3 tools/docs-audit.py --check
python3 tools/selftest_guard.py --selftest && python3 tools/selftest_guard.py
python3 tools/gui_guard.py --self-test && python3 tools/gui_guard.py
python3 tools/testhost_wiring_guard.py --selftest && python3 tools/testhost_wiring_guard.py --check
python3 -B tools/check-berry-naming.py --self-test && python3 -B tools/check-berry-naming.py
python3 tools/writable_globals.py --selftest && python3 tools/writable_globals.py --check
python3 -B tools/libc_surface.py --check && python3 -B tools/libc_surface.py --selftest
python3 tools/gen_abi.py --selftest && python3 tools/gen_abi.py --check
python3 tools/wire_ledger.py --selftest && python3 tools/wire_ledger.py --check
python3 tools/check-workspace-locks.py --offline
python3 -B tools/test-product-image-dispatch.py
for f in $(git ls-files '*.sh'); do bash -n "$f"; done
just --dry-run image-product qemu-virt-watch
```

## 实测证据

- **预算基线与收口**：Watch 旧构建 `bss_end=210896`、`bss_headroom=2096 B`；cfg 后 `bss_end=194520`、`data_end=172128`、`bss_headroom=18472 B`，增加 `16376 B`。desktop 同树结果为 `bss_end=210240`、`data_end=187248`、`bss_headroom=2752 B`。两者 `flat_size=flat_max=212992`、`flat_headroom=0`、`margin=2048`，正式 ARM64 budget gate 通过。
- **desktop 零漂移**：同树两次 `just build-user` 的 desktop svcmgr ELF SHA-256 均为 `ac818c7de347cea7e80aa6e80f73c638cdfbe1af5fcbcd242b4b084e0dd5dc7c`，flat SHA-256 均为 `5ec844963b8862405dc87b190fe727feb702866a81d46e59bbb738d671120c0d`；逐字节 `cmp` 通过。
- **Watch 产品镜像**：`just build-user-watch`、`just image-product qemu-virt-watch` 通过；镜像为 `117440512 B`（96 MiB + 16 MiB keymeta），镜像 SHA-256=`da9a59c3d8b487aaafcffa08c1f3dc5d223e1f2f64a5d0c3e9443c532b717ba4`。`verify-product-image` 在显式 `CARGO_TARGET_DIR=$PWD/cargo-target` 下通过，盘内四件、清单与源件一致，`recipe=build-user-watch`，Watch flat SHA-256=`076826abb50f17ff276ff68da1ea8478a08606649a732394bdbf19ac2795f83d`。
- **纯产品 EFI/pflash 运行**：在未注入任何 `etc/tree-query` fixture 的 `berryos-qemu-watch.img` 上运行 `berryctl tree-query 3 208` 与 `berryctl tree-query 3 103`；serial SHA-256=`dbfa55b4b5efa20f69e7c22eb04cc2d379ecfad7b632d5155e66a3c0c5eb5da5`。实收 `READY_DIAG state=DEGRADED product=berryos-qemu-watch board=qemu-virt reason=OPTIONAL_DEGRADED target=crown cap=input:crown policy=optional detail=unavailable form=watch screen=present gpu=ok appd=absent launcher=absent net=absent`，与产品基线一致。
- **Watch heap 与 semantic query**：实收 `bsh: WATCHENTER peak=48 dyn=0`；208 leg 三次 query 均 `entries=4`，并回 `berryctl: tree-query done rounds=3 probe=208`；103 leg 回 `seq=2 small required=208 unchanged`，前后 cap=208 的 seq1/seq3 仍成功，随后 `berryctl: tree-query done rounds=3 probe=103`。同一纯产品会话退出时实收 `bsh: WATCHEXIT peak=12016 dyn=0`。serial 中 `EXCEPTION=0`、`PANIC=0`。
- **常规 Watch EFI receipt**：不带 tree-query 命令的纯产品启动 serial SHA-256=`96b154879b854a300af5c168253050f1ee72b8a8c047be08c3b75aa0534968ad`；实收 `WATCHENTER peak=48 dyn=0`、`WATCHEXIT peak=11280 dyn=0`、一条 READY_DIAG，`EXCEPTION=0`。
- **Watch host/package**：`test-watch-shell.py` 合同、`test-watch-semantic-budget.py --self-test`（23 mutation/boundary checks）、`smoke-forms.py --self-test`、`test-watch-cpio-package.py --self-test`、`test-product-contract.py --self-test`、svcmgr budget self-test 均通过。包体门记录 core anchors 在席，launcher/app 禁止项保持成立。
- **common gates**：docs-audit `settled_checked=73/73`；selftest_guard `291` tools、0 漏接线；gui_guard 9 个现役 GUI app；libc surface 869 rows；writable globals 163 entries；testhost wiring 140 members（138 wired，2 个既有带理由豁免）；wire ledger 87 ops/7 protos；workspace locks 94；product dispatch 13 tests OK；tracked shell `bash -n` 全过；Watch image-product dry-run 保持 `build-user-watch → cargo build → build-boot` 顺序。

## 边界

- 真实 EFI/pflash + QEMU/TCG 证据为 `PROVEN(sim)`；真实硬件、功耗/唤醒计数、表冠实机为 `NOT_PROVEN`。
- 首次无显式 `CARGO_TARGET_DIR` 的 verify invocation 解析到全局 `~/.cargo-target`，记录为 `NOT_RUN(path mismatch)`；随后按固定配方显式钉定 `CARGO_TARGET_DIR=cargo-target` 重跑并通过。该环境问题未计入产品失败。
- 专门注入 `etc/tree-query` 的 disposable image 仅作先行诊断，**不作为本轮证据**；本轮 semantic receipt 全部来自纯产品镜像。
- 本轮没有编辑 `docs/轮次实施记录.md`，也没有重建 worktree 或改动主 checkout。
