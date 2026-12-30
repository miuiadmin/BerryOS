### 方向 6.9 桌面 run 目录生产者（2026-12-31）

本片新增 `berry run --product qemu-virt-rich --reload-debug [--keep]`：先以本树
`CARGO_TARGET_DIR=cargo-target` 的 `just build` 产出内核，再复用
`just image-product` 产品配方、`cpio_filter.py`、Rust `mkimage --gpt` 与现有
EFI/pflash/串口 chardev 形，生成带既有 `etc/dev-loop-debug` /
`etc/dev-loop-profile` 门的非生产 APP_RELOAD 派生盘。命令保持
`<run>/serial.sock` 会话并等待 `bsh> ` 与 `dev-loop: profile armed
transport=rootfs-reemit`，同目录保留 BUI1 fixture 与 `serial.sha256`。

`berry dev reload-assert` 在显式 `--source` 缺席时复用该 run 目录的同一 fixture，
仍只驱动现有 `berryctl reload` / APP_RELOAD ACK 与 `semantic-stable` oracle；
谓词失败为 rc=8，宿主不发第二次 reload。未新增 wire type、syscall 或生产
sentinel；真实 EFI 正负闭环与门禁收据以本次运行记录为准。

#### 本次运行收据

- `tools/berry` `cargo nextest`：485/485 PASS；`docs-audit --check`、命名自检、
  writable-globals、testhost wiring、product dispatch、`libc_surface`（869）、
  `gen_abi`、`wire_ledger`（87 ops / 7 protos）、workspace locks（95）均 PASS。
- TCG EFI 正例（`--accel tcg`）观察到 `KVA ok`、`bsh> `、
  `dev-loop: profile armed transport=rootfs-reemit`、`APP_RELOAD armed`、
  `LAUNCH ok`；`serial.log` SHA-256 =
  `2bf02878111d3adce4e55434afc3be92f4aba3378e036dd673ff4976ddafcabb`。
  `reload-assert --assert status=applied` 回执 PASS，实测
  `APP_RELOAD ACK request=1 status=applied generation=1 committed_frame=1` 与
  `dev-loop: semantic-stable generation=1 frame=1 nodes=ok`。
- 同一会话负例 `--assert generation=999` 回执 FAIL、rc=8，oracle 观察到
  `generation=1`；无第二次 reload、无 `generation=2`，serial 只保留首次 ACK。
- 初次默认 HVF 腿在来宾精确报出 `KVA alias check failed: TTBR1 high-half not translating`
  并退出，记 `NOT_PASS`；同一构建、同一派生镜像切换到 TCG 后取得上述 EFI
  PASS。因此该结果归因于 HVF 下的 AArch64 TTBR1/high-half 翻译边界，不能归因
  于陈旧内核。生产 READY、真实 SEMTREE/P0 记录、第三方应用、真机与 GPU/输入
  硬件支持均 `NOT_PROVEN`。
- 修正（方向 6.10，2026-12-31）：上述归因不成立——根因是 QEMU 11.2 HVF 缺省平台
  vGIC（真 GICv3，TYPER 无 A3V/No1N）被 `gic::detect_version` 误判为 GICv2，
  TTBR1/高半翻译全程正常；修探测后 HVF 缺省机型 `KVA ok` 到 `bsh> `，HVF/TCG
  回执同形，见 `2026-12-31-arm64-hvf-kva-alias.md`。
