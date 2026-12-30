### 方向 12.9k x86 内核实余量回收（2026-12-30）

> 现行口径：以[统一标准](../x86桌面运行链与可插拔桌面-v1.0.md)为准；本轮仅保留历史证据，旧计划/缺口不再作为现状引用。

#### 结果

本轮只改 x86_64 内核路径，没有改 ARM64、共享 crate、`gen_abi`、
`wire_ledger` 或 `libc_surface`。产品 kernel 的实测文件从 `2,093,824 B`
降到 `2,048,768 B`；`.text` 从 `87,492 B` 降到 `75,828 B`，`.rodata`
从 `782,100 B` 降到 `779,172 B`，因此真实 `.text + .rodata` 回收
`14,592 B`。最终 ELF SHA256 为
`4bfa16d4dd4451cf10a574b7e01d434f127756293a1fa8d3571681601ae75afa`，
PT_LOAD 最大段 `0x11f030`，仍远低于 4 MiB 上限。

#### feature / recipe 审计

- `bsh-start`：x86-desktop EFI 产品和 `image-product` 的 x86 kernel
  入口仍显式启用。桌面 EFI 路在 `bsh_start::run` 直接进入 supervisor，
  因而 `efi_user_stack`、`efi_user_tls`、`efi_rootfs_payload`、
  `sys_roundtrip_payload` 以及旧 CPL3 rootfs 探针在 `bsh-start` 产品中
  不可达；这些代码改为 `cfg(not(feature = "bsh-start"))`。默认 PVH/诊断
  构建仍保留它们，供没有 `bsh-start` 的路径使用。
- `x86-rsp`：新增长期开关，只有显式请求它才编译完整
  `debug_target`、CPL3 trap hook 和交互 RSP target。默认产品关闭它，
  因为桌面产品只需要 UserDebug gate、crash rollback 和四行 debug
  receipt；完整 RSP 目标属于独立调试工具。CI/justfile 的 RSP self-test
  仍保留，且没有被误报成 QEMU 证明。
- `bsh-trace`：没有关闭。`justfile` x86-desktop kernel recipe（约
  3870 行）仍显式带 `bsh-trace`，产品路径恢复了
  `x86_trace::install()`，并保留轻量 UserDebug 四行回执。原因是 crash
  rollback 的 `CRASH_DEBUG` 必须读取 `x86_trace::armed()`；若只把
  `debug_target` 一起裁掉而漏掉 install，crash trigger 会静默消失。
- `bsh-blk`：没有从产品 recipe 移除；x86-desktop/headless 的 recipe
  仍显式带 `bsh-blk`，`bsh_blk.rs` 仍消费 `map_mmio_2m`。MMIO 页表池和
  mapper 仅以 `cfg(feature = "bsh-blk")` 收编，未影响 virtio-blk/data
  disk 路径。没有 `bsh-blk` 的独立 x86 构建默认不携带这组设备代码。

CI/recipe 引用核对：`.github/workflows/public-ci.yml` 的 x86 job 仍显式
覆盖 `bsh-start`、interactive/exec/session 族、`build-x86`、真实 kernel
handoff、mini shell `--storage`/`--large` 和 x86-headless product；
`justfile` 的 product build 仍使用
`bsh-session,bsh-exec,bsh-clock,bsh-archive,bsh-pipe,bsh-ramfs,bsh-env,bsh-blk,bsh-trace,bsh-ipc`，
EFI 构建仍使用 `bsh-start`。因此本轮没有把仍有消费者的 feature 静默移走。

#### OVMF / receipt

四腿均使用同一 `smoke-x86-desktop.py` 判定器，并逐腿执行 `--verify`：

- normal：`semtree=PASS`，`supervisor_rollback=NOT_PROVEN`，
  `debug_selector=false`；
- `--crash-debug`（带 `X86_CRASH_ROLLBACK_DEBUG=1` fixture）：
  `supervisor_rollback=PASS`，`debug_baseline=true`，
  `crash_trigger=true`、`terminated=true`、`lease_revoked=true`、
  `lease_backing_retained=true`。该腿在触发 launcher 后提前终止，
  所以 `semtree=NOT_PROVEN` 是专属 rollback 形态；
- `--negative-debug`：`debug_gate_negative=PASS`，
  `supervisor_rollback=NOT_RUN(reason=production-form negative: trigger inert by design)`，
  `debug_baseline=true`，`semtree=PASS`；
- `--no-enter`：与 normal 相同的 `semtree=PASS` / 非 debug gate 形态。

四腿共同观察到 `tier_wm=PASS`、`frame_present=PASS`、
`client_frame=PASS`、`bounded_teardown=PASS`；本地端口的 PS/2 input
桥接和稳态 launcher frame 按工具合同仍分别标为 `NOT_PROVEN`，没有提升
为 PASS。

#### CI 同款 x86 legs

- mini shell `--storage`：PASS。SATA/GOP/PS2、serial disabled 的像素
  token、USB/serial no-VGA 两个 archive 变体、save/recover/fallback/
  removed/both-bad/wrong-serial/wrong-header 全部通过，raw SHA256
  保持 `075318489792025a0d7db55399c1248add6607e2beac50aed694fd41ab7a26cb`。
- mini shell `--large`：PASS。SATA/GOP/PS2 与 USB/serial no-VGA 两个
  archive 变体通过，raw SHA256 为
  `ad469b37d174644d33899377163b55ce72b1103613a265043d69ff19667965ea`。
- x86 host contracts：`bsh_channel` 12/12、`bsh_links` 5/5、
  `efi_gop` 9/9、`bsh_lease` 3/3；x86 static gate self-test
  `35 mutations rejected`，实际 static gate exit 0。
- `image-x86-kernel-probe` / full public-CI handoff、headless product
  QEMU 和 full RSP target QEMU 在本机没有冒充 PASS；未观察到的部分仍按
  工具合同记为 `NOT_RUN` 或 `NOT_PROVEN`。

#### ARM64 boundary

`git diff --quiet HEAD^ HEAD -- arch/aarch64 user trapface hofface telface confont`
通过；本轮唯一源码变更均位于 `arch/x86_64`。因此 ARM64 与共享源码相对
本轮父提交逐字节零 diff；未把该源代码证明冒充成 ARM64 guest boot proof。

#### Gates

`docs-audit --check`、`docs-audit --self-test`、`selftest_guard`、
`gui_guard`、`testhost_wiring_guard --check`、naming self-test/live、
`writable_globals --check`、product dispatch、`libc_surface --check`、
`gen_abi --check`、`wire_ledger --check` 均在本轮通过；x86 host tests、
x86 static gate、default `just build-x86` 和 clean `image-product x86-desktop`
也已通过。
