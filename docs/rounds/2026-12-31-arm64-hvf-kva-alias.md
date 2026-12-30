### 方向 6.10 ARM64 HVF 下 KVA alias 检查 panic 根因与修复（2026-12-31）

同一枚 `qemu-virt-rich` 产品盘，`-accel tcg` 能到 `bsh> `，`-accel hvf -cpu host`
却在 `BerryOS boot` 后立刻 `KERNEL PANIC … KVA alias check failed: TTBR1 high-half
not translating`（方向 6.7/6.9 两轮均记为 HVF 专属、归因「TTBR1/high-half 翻译边界」）。
本片以全串口复现并把根因钉到 **GIC 版本探测**：TTBR1/TCR/高半翻译全程正常，坏的是
内核把 QEMU 11.2 HVF 缺省的 GICv3 平台 vGIC 误判成 GICv2。修复只动 `arch/aarch64/src/gic.rs`
的版本探测（按架构必备字段识别 GICv3、正向识别 GICv2、未识别即 fail-closed 停机）；
`mmu::kva_alias_probe`（KVA 别名自校验，安全不变量）一字未改，ABI 账本与 x86 内核零改动。

#### 复现与证据链（本机 Darwin arm64 / QEMU 11.2.0 / 同一产品盘）

- 旧内核（HEAD 2a8d09e50 本树重建）`-machine virt -accel hvf -cpu host`：串口
  `BERRYBOOT ok` → `1BerryOS boot …` → `KVA alias check failed: TTBR1 high-half not translating`。
  panic 文本由高半 `.rodata` 经高半 UART 发出，说明 TTBR1 对取指、只读数据与 Device
  MMIO 均已翻译；失败只可能落在探针的**值比对**（RAM 魔数或 GIC 身份）。
- QEMU 机型事实（`info mtree` / `info qtree`，CPU 冻结）：HVF 缺省 `dev: hvf-arm-gicv3`，
  `gicv3_dist 0x08000000-0x0800ffff` + `gicv3_redist_region`，无 `gic_cpu` 区；TCG 缺省
  `dev: arm_gic`（GICv2，`gic_dist`/`gic_cpu`）。HVF 下 `-machine virt,gic-version=2`
  被 QEMU 直接拒绝：`qemu-system-aarch64: HVF does not support GICv2 emulation`；
  `gic-version=3` 仍是 `hvf-arm-gicv3`——HVF 只有平台 vGIC 一条路，不是可选项。
- 分发器寄存器实读：HVF 平台 vGIC `GICD_TYPER=0x0478001f`（`IDbits`=0xF，
  bits[25:24] A3V/No1N 皆 0），`GICD_PIDR2`@0xFFE8 = 0x30（修订号 3 = GICv3），
  @0xFE8 读 0；TCG GICv2 `GICD_TYPER=0x00000008`，`GICD_PIDR2`@0xFE8 = 0x2b（修订号 2）。
- 内核侧（诊断构建，HVF 缺省机型）：`gic::detect_version` 旧判据
  `typer & (0b11<<24) == 0b11<<24` 不成立 → 返回 2 → `init_v2` 驱动一个 GICv3 →
  `kva_alias_probe` 按 v2 偏移读 `GICD_PIDR2`@0xFE8 得 0 ≠ 修订号 2 → `gic_ok=false` → panic。
  同一构建 RAM 探针（`PROBE_MAGIC` 高半读回）为真。
- 旁证：旧内核 + `-machine virt,kernel-irqchip=off -accel hvf`（改走 QEMU 用户态 GICv3，
  TYPER 带 A3V/No1N）即刻 `KVA ok` 并到 `bsh> `——同一 ELF、同一 TTBR1/TCR，只换 GIC 实现即过，
  彻底排除 RAM/TTBR1/TCR/4KiB 粒度/stage-2/缓存。
- QEMU 源（v11.2.0）：`hw/intc/arm_gicv3_hvf.c` 的 `hvf_gicv3_realize` 调
  `gicv3_init_irqs_and_mmio(s, hvf_gicv3_set_irq, NULL)`——分发器 MMIO 不挂用户态 ops，
  由 Hypervisor vGIC 应答；`hw/intc/arm_gicv3_dist.c` 用户态模型的 TYPER 写死
  `(1<<25)|(1<<24)|…|(0xf<<19)`。旧判据正是把这个用户态实现常量当成了 GICv3 版本标志，
  而 A3V/No1N 在架构上只是可选能力位。

#### 修复（`arch/aarch64/src/gic.rs`，仅此一文件）

- `detect_version`：GICv3 判据改为 `GICD_TYPER.IDbits`（bits[23:19]）非零——GICv3 必备字段、
  GICv2 该域 RES0，对 QEMU 用户态 GICv3（IDbits=0xF）、HVF 平台 vGIC（IDbits=0xF）与
  TCG GICv2（0x8 → 0）三者同时成立；非 QEMU 板仍按 MADT 声明取 v3。
- 否则**正向**验 GICv2：`GICD_PIDR2`@0xFE8 修订号 == 2 才返回 2（旧逻辑在此无条件回落 v2）。
- 两者皆非 → `init` 打印 `GIC: TYPER=… PIDR2@0xfe8=… -> unsupported, halt` 后
  `halt()`（boot DAIF 全屏蔽，真停）——未识别分发器 fail-closed，不再按 v2 猜驱动后把
  误导性的「TTBR1 not translating」留给 KVA 自校验。
- `mmu::kva_alias_probe` 不动：修复后 HVF 下 `is_v3()` 为真，按 v3 偏移 0xFFE8 读到修订号 3，
  RAM 魔数与 GIC 身份双探针同过，`KVA ok`。

工具面只动 `tools/smoke-desktop-rt.py` 的 HVF 分支：注 `opt/berry/accel=hvf` 平台自识键
（FP-FPSR 判例 2026-11-13，`berry` 的 `qemu.rs fwcfg_plan` 与 `gui-prod-smoke` 同源）——
QEMU HVF 后端不保存/恢复 guest FPSR，ktest 的 FPSR 对拍在该后端恒红，键只豁免该断言、
其余 ktest 照跑；不注时本腿在 `FPING` 后 `KERNEL PANIC at kernel/src/ktest.rs:4321:9
FP：MAIN 的 FPSR 未恢复`（本机实见）。TCG 分支零漂移；`fwcfg-check` 49 键两侧一致。
`berry` 启动器、justfile、机型参数均未改——HVF 走 QEMU 缺省机型即过。

#### 本次运行回执

宿主 Darwin 27 arm64 / QEMU 11.2.0；内核 ident `fb5ebf998bd7`（本片里程碑提交，树内容与
终提交一致）；全部用本树 `CARGO_TARGET_DIR=cargo-target` 产物与同一产品盘。

- 复现（基线 2a8d09e50 本树重建，产品盘 sha256 90e918799492423e…）：HVF 缺省机型
  `1BerryOS boot …` → `KVA alias check failed: TTBR1 high-half not translating`；同盘加
  `-machine virt,kernel-irqchip=off` 即 `KVA ok` → `LAUNCH ok` → `bsh> `（旁证）。
- 诊断构建（修复前 + 临时探针）：HVF 缺省机型 `GIC: TYPER=0x0478001f PIDR2@0xfe8=0x0
  -> unsupported, halt`，随后 0xFFE8 读回 0x30（修订号 3）。
- 修复后 `just build` / `just image-product qemu-virt-rich` / `just verify-product-image` 全绿；
  同产品盘 HVF 缺省机型直启 `KVA ok` → `HANDOFF ok ver=4` → `ROOTFS ok` → `gui-wmd: up`
  → `WMSUB ok` → `LAUNCH ok` → `bsh> `，无 PANIC/EXC。
- `berry run --product qemu-virt-rich --reload-debug --keep`（两腿同一派生盘 sha256
  12fc234a28e43d02…，memory 1024MiB，`kernel_from_tree=true`）：
  - `--accel hvf`：`run-desktop: PASS run=~/.berry/run/1798663959-983377000-64410-run-desktop`；
    `KVA ok`、`eco: VER ok fb5ebf998bd7`、`dev-loop: profile armed transport=rootfs-reemit`、
    `APP_RELOAD armed`、`bsh> `、`LAUNCH ok`；`berry dev reload-assert APPDEMO --assert
    status=applied` PASS rc=0（`APP_RELOAD ACK request=1 status=applied generation=1
    committed_frame=1 diagnostic=committed`，`dev-loop: semantic-stable generation=1 frame=1
    nodes=ok`），负例 `--assert generation=999` FAIL rc=8；serial sha256 26bae6e7d3160814…。
  - `--accel tcg`：同形 PASS（run …-89995-run-desktop），正例 rc=0 / 负例 rc=8，ACK 与
    semantic-stable 行逐字同形；serial sha256 73ce7c878c0c75b1…。
  - 两腿有序标记骨架 `KVA ok / HANDOFF ok ver=4 / MMAP ok / ROOTFS ok src=handoff / PIWH ok /
    DPG ok / gui-wmd: up / gui-inputd: up / WMSUB ok / dev-loop: profile armed / APP_RELOAD armed /
    LAUNCH ok / APP_RELOAD ACK … / dev-loop: semantic-stable …` 逐项一致。
- `python3 -B tools/smoke-desktop-rt.py --vars …/edk2-aarch64-vars.fd --output …`：
  `--accel hvf` PASS（`berry.desktop-rt.v1`，rounds=2，terms [4,4]，runtime_chain=True，
  commit fb5ebf998bd78263af2074217b6160168b98728a，log sha256 6f78379b4b7179fc…）；
  `--accel tcg --timeout 600` PASS（同 rounds/terms/runtime_chain/commit，log sha256
  e0d9cd39f21fd21e…）。两腿 `eco: rt`/`desktop:` 有序序列 30 条逐项一致，零
  `KERNEL PANIC`/`EXC panic`。
- 宿主门禁（本树）：`docs-audit.py --check` PASS（rounds_files=81）；`selftest_guard.py` 静态
  PASS（294 件 0 漏接线），`--run` 在第 87 行 `hostgate.py --selftest` 红（125 过 1 败
  「重活入口：调用方给 500，实际被压到策略让场线之下」）——同机**未改动的**主 checkout
  同样 125 过 1 败，属宿主负载/交换区环境项而非本片；`gui_guard.py` rc=0 + self-test 绿；
  `testhost_wiring_guard.py --check` PASS（138 接线 / 2 豁免）；naming self-test 56 mutations +
  live PASS；`writable_globals.py --check` ok（162）；`test-product-image-dispatch.py` OK；
  `libc_surface.py --check` 869 rows；`check-workspace-locks.py` 95/95（无参与 `--offline`）；
  `gen_abi.py --check` PASS（49 号五面一致）；`wire_ledger.py --check` PASS（87 ops）；
  `test-x86-static-gate.py --self-test` 35 mutations；`test-desktop-boundary.py` OK；
  `fwcfg-check.sh` 49 键一致；`py_compile` OK；`just --dry-run test-host` rc=0。bash -n：
  无 shell 改动，`NOT_RUN(n/a)`。

#### 边界

- 终提交为里程碑提交 squash 而来，回执里的 ident `fb5ebf998bd7` 是里程碑 SHA（树内容与终
  提交一致），不是终提交 SHA。
- 真机、VirtualBox/VMware 前台、QEMU 11.0.x 及更早版本的 HVF 行为本轮未复验（NOT_PROVEN /
  NOT_RUN）；HVF 回执均为 QEMU 11.2.0 平台 vGIC 上的仿真证据。
- 带 `--accel hvf` 的其它冒烟（desktop-steady / svcctl-reload / desktop-online / gui-prod /
  frame-gate20 / desktop-calib）本轮未逐一实跑（NOT_RUN）；它们启动的同一内核已随本片修复。
- KVA 别名自校验、TCR/TTBR 几何、stage-2 映射与缓存维护均非根因，本片零改动；
  `kernel-irqchip=off` 只是诊断旁证，不是本片的落地方案。
