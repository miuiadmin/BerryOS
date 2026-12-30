### 方向 4.13 x86 可插拔桌面：审计 + 热启停首片（2026-12-30）

> 现行口径：以[统一标准](../x86桌面运行链与可插拔桌面-v1.0.md)为准；本轮仅保留历史证据，旧计划/缺口不再作为现状引用。

基线 `76d0044f8`。方向 4 裁决不重投：无头纯 Shell 是基座，桌面是可插拔层。本片三件：把 ARM64 既有机制与 x86 缺口逐文件审计落账（[x86可插拔桌面设计-v1.0.md](../x86可插拔桌面设计-v1.0.md) §2——装配期签名层 `layer_install=signed`、`desktop_tx::StartTxn` 账本与 `berry-pkgtx::DesktopResidue` 已在，x86 缺同靴多代 cohort、门控控制通道与面向无头基座的安装/卸载）；实现最小的真实步——同一 init 下桌面组合的热停与热起，零残留只认回执；§4 把安装路径、bsh 按需启停、卸载账本与生产控制面写成带机检口径的**计划**。没有新 syscall / wire op / tag；生产启动流程、`products/x86-headless` 合同与 rootfs 不变。

#### 基线发现与内核修整

`76d0044f8` 的 `just image-product x86-desktop` 在本树干净构建即红：`KERNEL.ELF 2097920B > EFI 暂存帽 2097152B`（超 768 B，12.9i 合入后 .rodata 多 48 B 把文件推过页界）。根因不是代码体积：孤儿 `.got`（32 B）被 lld 排在 `.bss` 之后、同一个 RW PT_LOAD 内，数据段的 filesz 因此覆盖整个 `.bss` 跨度，文件带着 1,200,144 B 零填充。`arch/x86_64/link-x86.ld` 把 `.got` 收回 `.data`：内存映像只差这 32 B 的位置，`KERNEL.ELF` 三种桌面盘同值 `900,040 B`（sha256 `92481ae20565…`；`.text 0x15814`、`.usrprog 0x908`、`.rodata 0xbf05c`、`.data 0x3940`、`.bss 0x125010`），帽内余 `1,197,112 B`；EFI 装载器 `boot_stage_x86_efi` 本就按 filesz/memsz 分治（尾部清零），跨度门 [64,68) MiB 不变。

#### 实现

- **门（三道缺一不点火）**：fw_cfg `opt/berry/debug-gift=1` + `opt/berry/build-type=userdebug|eng`（复用 6.8/12.9g 既有 `x86_trace::armed()`）；rootfs 恰有 `etc/x86-desktop-hotplug-debug`（只在 `X86_DESKTOP_HOTPLUG_DEBUG=1 just image-product x86-desktop` 时经 `cpio_filter --add` 追加，`bsh_start.rs` 归档白名单显式登记）；内核 `HOTPLUG_DEBUG` 只在 1+2 同时成立时置位并经既有 env 消息向 init 递送 `BERRY_X86_DESKTOP_HOTPLUG=1`，与 12.9g 崩溃夹具互斥（justfile 拒双开，冒烟拒双 marker 盘）。
- **内核（`arch/x86_64/src/bsh_supervisor.rs` / `efi_gop.rs` / `bsh_links.rs`）**：`Task::stage` 在门内允许 `Reaped` 窗以新代重入，进程句柄带代数（`PROCESS_BASE + (gen << 8) + window`），旧代进程名永远回 `-EBADF`；guifbd 停止时 `ServiceFb::release` 清零两幅借用尾、两枚租约名死亡、两段帧孔径撤出服务页目录（GOP scanout 映射保留），新一代 guifbd 重新 `create`/`map`；完全关闭的 `Links` 对可被下一代复用；`stop_child` 统一收口子进程的租约/端点并在 inputd 停止时收回内核键盘端；租约撤销回执扩到热启停门；门内 cohort 轮次帽翻倍（1,048,576），生产 524,288 不变。三件均有独立 host 测试（`bsh_links` 7 腿含死对复用与容量、`efi_gop` 10 腿含 release 后再借、`bsh_lease` 3 腿）。
- **init（`user/bins/svcmgr/x86/src/main.rs`）**：`supervise` 首行只在 env 在场时分派到 `supervise_hotplug`，生产有界探针逐字保留（逆序撤销循环抽成 `undo` 共用，行为同形）。`Generation::start(gen)` 复用开机探针的装配序（七对端点、`StartTxn::begin(gen)`、四件 START_ORDER、帧租约交接、`boot frame seq=1`、`WM_ROLE_SHELL` 私有端、launcher `gifts=5`；夹具不带 TREE_QUERY 导出器，launcher stdin 礼物为 0）；`wait_live` 以 12 s 客体时间为帽等 `LAUNCH ok` 与 guifbd 的 `guifbd: F sid=ffff … px>0` 客户端帧轨迹再保持 3 s；`hot_stop` = `note_live_failed(Launcher)` → 逆序 undo → 关闭 init 七个控制端 → init 表清零 → 15 个名字逐个要求内核 `-EBADF`（4 个进程名走 init 请求块，11 个通道/端点名走真实 wait 桩）；gen 2 live 后复验 gen 1 的 4 个进程名仍全死，再走普通探针自己的 `preload rolled back`。

#### 实跑命令与回执（OVMF/q35/TCG，`CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER=`，每腿前 1 分钟负载 < 10，单 QEMU）

```sh
# 干净构建（每次 rm -rf cargo-target/x86-desktop tools/mkimage/cargo-target）
just image-product x86-desktop                 # 生产盘 ROOTFS.CPI 4,141,056 B
X86_DESKTOP_HOTPLUG_DEBUG=1 just image-product x86-desktop   # 4,149,248 B（帽 4,194,304 B，余 45,056 B）
X86_CRASH_ROLLBACK_DEBUG=1 just image-product x86-desktop     # 4,149,248 B；三盘内核字节同 92481ae20565…
just image-product x86-headless                # ROOTFS.CPI 2,785,280 B
# 七靴（均 --image 指向对应干净盘，verify 按原盘/串口/PPM 重算）
just smoke-x86-headless-product /opt/homebrew/share/qemu/edk2-x86_64-code.fd /opt/homebrew/share/qemu/edk2-i386-vars.fd
python3 -B tools/smoke-x86-desktop.py --output out/logs/x86-desktop && … --verify out/logs/x86-desktop
python3 -B tools/smoke-x86-desktop.py --no-enter --output out/logs/x86-desktop-no-enter && … --verify
python3 -B tools/smoke-x86-desktop.py --negative-debug --output out/logs/x86-desktop-negative && … --verify
python3 -B tools/smoke-x86-desktop.py --hotplug-debug --output out/logs/x86-desktop-hotplug && … --verify
python3 -B tools/smoke-x86-desktop.py --hotplug-negative --output out/logs/x86-desktop-hotplug-negative && … --verify
python3 -B tools/smoke-x86-desktop.py --crash-debug --output out/logs/x86-desktop-crash && … --verify
```

- **生产正例 `berry.x86-desktop.v7`**：`tier_wm=PASS`、`frame_present=PASS`（`boot_rgb=96b129b6` 同 12.9f）、`client_frame=PASS`（`launch.ppm` sha256 `45f63ebf…`）、`bounded_teardown=PASS`、`semtree=PASS`、`signature_refused=PASS`、`tree_client_reap_code=0`，`READY_DIAG state=UNREADY target=vblk`，bsh VMO×2/IPC×1 与 PS/2 随机回显；`--no-enter` 同形；`input_bridge`/`supervisor_rollback` 仍 `NOT_PROVEN`（回退与崩溃路径不在该腿）、`status=NOT_PROVEN`（稳态）。零 `svcmgr: hotplug`、零 `frames released`/`leases revoked` 行。
- **生产负例（selector 打无 marker 盘）**：`debug_gate_negative=PASS`——仅 6.8 原四条 `DEBUG gate/target/stop/exited`，`crash_trigger/terminated/lease_revoked` 均 false，四键 PASS。
- **热启停夹具 `--hotplug-debug`**：`hot_stop=PASS`、`hot_restart=PASS`、`tier_wm=PASS`、`frame_present=PASS`、`client_frame=PASS`、`bounded_teardown=PASS`。串口真实顺序：`hotplug gen=1 begin` → 四子 `hp=77824..77827`、`gifts=8/6/8/5`、三条同值 tier、`WM shell attached sid=1`、`LAUNCH v=1`、三窗、`PANEL ok hz=60`、两幅 `frame mapped … 4096000`、`GOP flip seq=1 rgb=96b129b6`、`boot frame presented seq=1`、`guifbd: F sid=ffff … px>0`、`LAUNCH ok` → `hotplug gen=1 live mask=0x0f` → `X86 launcher leases revoked gifts[5]=0 gifts[6]=0 backing=retained` → `reap berry-launcher code=-9` → `WM shell detached` → `reap gui-wmd/gui-inputd code=-9` → `X86 guifbd frames released created=0` → `reap guifbd code=-9` → `hotplug gen=1 stop residue=0 stale=15/15` → 两代之间零子进程输出 → `hotplug gen=2 begin` → 第二套同形判据全部再现（`hp=78080..78083` = 进程句柄 `+0x100` 代数，`boot2.ppm` 指纹同 `96b129b6`，`launch2.ppm` sha256 与第一代逐字节相同 `45f63ebf…`）→ `hotplug gen=2 live mask=0x0f` → `hotplug gen=1 process-names-dead rejected=4/4` → 第二次热停同形回执 → `preload rolled back` → `READY_DIAG state=UNREADY … target=vblk` → `X86 init grants revoked` → bsh 与 PS/2 随机回显。该腿 `supervisor_rollback=NOT_RUN(reason=hotplug fixture: crash path not exercised)`、`semtree`/`input_bridge=NOT_PROVEN`、`status=NOT_PROVEN`。
- **夹具负例 `--hotplug-negative`（marker 盘不带 fw_cfg 对）**：`hot_gate_negative=PASS`——零 `DEBUG` 行、零 `svcmgr: hotplug ` 行、零 `frames released`/`leases revoked` 行，普通探针 `tier_wm/frame_present/client_frame/bounded_teardown/semtree=PASS`。
- **12.9g 崩溃夹具回归 `--crash-debug`**：`supervisor_rollback=PASS`、`input_bridge=PASS`、`crash_trigger/terminated/lease_revoked/lease_backing_retained/wm_detached/rollback` 全真，`bounded_teardown=NOT_PROVEN`（崩溃腿不冒充 live teardown，同 12.9g）。
- **无头基座 `berry.x86-headless-product.v16`**：`just smoke-x86-headless-product` 退出 0（EFI→bsh>、`uname`/`sysinfo`、true/false/seq/wc/printenv 25 窗、FAT16 读写、随机回显、exit 回新会话），`image-product` 的 `verify-product-image sources` 三源一致。

#### 门禁

`docs-audit --check`（73/73 定稿、209 件索引、rounds 契约）与 `--self-test`（19 变异）、`selftest_guard`（291 件 0 漏）与自检 35/35、`gui_guard`/`--self-test`/`--edge`（8 应用）、`testhost_wiring_guard --check`（138 接线 2 豁免）、`check-berry-naming` 自检 56 变异 + 实扫（247 包 21 bin，stale=0）、`writable_globals --check`（163）、`test-product-image-dispatch`、`libc_surface --check`（869）、`check-workspace-locks` 无参/`--offline`（95）、`gen_abi --check`（49 号五面一致）、`wire_ledger --check`（87 op 7 proto）、`smoke-x86-desktop --self-test`（含热启停解析正负矩阵）、`test-desktop-boundary` 11/11、`test-desktop-steady-boundary` v4、`just --dry-run test-host`、内核三件 host 测试——全部在本树实跑通过。ARM64 `svcmgr` 源码零改动（本片只改 x86 crate），预算门与 steady/rollback/BUI 自检未重跑（`NOT_RUN`）。

#### 尺寸与边界

GPT 盘 `118,489,088 B`；`KERNEL.ELF 900,040 B`（帽 `2,097,152 B`）；`ROOTFS.CPI` 生产 `4,141,056 B`、夹具 `4,149,248 B`（帽 `4,194,304 B`）。热启停只在非生产 marker + fw_cfg 双门夹具内成立，生产盘无 marker、无控制端点、无 bsh 命令；夹具不带 TREE_QUERY 导出器；「零残留」覆盖 init 可见的 15 个名字与内核回执里的帧对/租约/端点，归档、窗表与 rootfs 字节不变（没有可卸载的层）。安装路径（4.14）、bsh 按需启停（4.15）、卸载账本（4.16）与生产控制面（4.17）仍为计划；稳态、真机、VMware/VirtualBox、ARM64 来宾 `NOT_PROVEN/NOT_RUN`。
