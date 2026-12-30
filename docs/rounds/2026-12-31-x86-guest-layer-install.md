### 方向 4.16 x86 客机内桌面层安装与零残留卸载（2026-12-31）

基线 `2a8d09e50`。现行契约见[统一标准 §6](../x86桌面运行链与可插拔桌面-v1.0.md)。

**所有权**：宿主只投放、客机提交。`X86_DESKTOP_LAYER=signed just image-product x86-headless` 只把 `BMAN.JSN/BUNDLE.BAP/BUNDLE.SIG` 投到标准数据盘，保持原 `desktop-env` 六件 CPIO、pkgtx proof 和清单字节。`desktop-layer-stage.json` 标记 `installed=false`。旧 4.14 宿主装卸只在对照副本运行，绝不为客机修盘。

**门与事务**：父 bsh 已有 `BLK_RW` 512 B 写原语；8 KiB 只限 `fatwrite`，所以本轮没有降级为只读验证。signed 内核复用 `x86_trace::armed()` 的 fw_cfg 双门及 processargs 第二消息，默认产品没有装卸命令、生产哨兵或新 ABI。`desktop-install [BUNDLE.BAP]` 先走 4.15 流式验签，再审计盘形、写 `INSTALL.JSN`、双 FAT 和根扇区；收件箱簇链直接转为 `DESKMAN.JSN/DESKTOP.BAP/DESKTOP.SIG`，无第二份大包。收据同属 `berry.x86-desktop-layer.v1`，三件不含收据本身。`desktop-uninstall` 重新验证包、收据及完整盘形，恢复原目录、FAT 与 `HOSTPAT.TXT`，擦除原数据，再按扇区复读全盘后才报零残留。发布写错按逆序恢复；清零中断或回滚失败不发成功回执。

**复验入口**：`export CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER=`，签名构建后执行 `just verify-product-image x86-headless` 和 `just smoke-x86-desktop-layer /opt/homebrew/share/qemu/edk2-x86_64-code.fd /opt/homebrew/share/qemu/edk2-i386-vars.fd`。`receipt.json` 的 `guest_transaction` 分别记录客机提交、跨靴卸载、再次冷靴与变异，旧对照独立保留。

#### 实测：OVMF/q35/TCG 十靴

`5668f18755c0` 干净树、清空目标目录构建并复核：`KERNEL.ELF` 909,176 B，`ROOTFS.CPI` 3,170,304 B，包 4,808,704 B。镜像 SHA-256 `416386b1b5e05add949aaebbda7ca44cc63a6039bfd84b28b722e763b7318f35`，包 `d79dc2e72d13fd9ff4f188dbf998b015df56b7f8be26d556e9fe85c62d24bcca`。本次传第三参 `out/logs/layer-final`；`receipt.json` SHA-256 `69f59aebad8009b4c7c34964cfae88fd91e337cff748e0765a2615234edc8e44`。十次启动负载 16.93–19.80，逐条串口命令、状态、挑战应答及无 GUI 标记检查均通过。下文短提交号均为压缩前实测的构建标识，后续只补文档。

| 观察 | 8,396,800 B 数据盘 SHA-256 |
|---|---|
| 产品收件箱；无 fw_cfg 时即便设置同名 shell 变量，两个命令均报 `UserDebug gate closed`，盘未变 | `f339029e37f50b8fcd057120e58b2e8a2ae9a8ec39e8e7e844bbd42a9d87b50f` |
| `berry-verify BUNDLE.BAP` → `desktop-install: status=PASS files=3 started=false` → 读回 `INSTALL.JSN`；宿主 `inspect --state guest` 逐字节复核 | `0cb1420ab8aa85f85ed73340f028747ac303ef3a5bc751082940326dccce01b1` |
| 同一副本冷靴复读收据、`berry-verify DESKTOP.BAP` → `desktop-uninstall: status=PASS residue_zero=true files=0 handles=0 processes=0 started=false`；再冷靴只剩 `HOSTPAT.TXT`，包与收据均缺席。两次整盘等于 `mkfat.build_data_disk()`，独立 `--check-data-disk` 通过 | `d3d9e90dbbfd55b6515145103c83814dcabd923a4df7b74e6cd614bb0d60eaa4` |

独立负例 4/4：翻包字节（盘摘要前缀 `8c4d75e4`）、缺 `BMAN.JSN`（`e72c70a9`）、错 `BUNDLE.SIG`（`76ee95f1`）均拒安装；损坏 `INSTALL.JSN`（`2764227c`）拒卸载。各自 `REJECTED`、退出码 1、前后整盘字节恒等。另两靴保留 4.14 宿主安装/卸载回原盘、篡改无半装和 4.15 客机 `DESKTOP.BAP` 通过 / `TAMPER.BAP` 拒绝。

#### 本树本地回归

- 默认 `x86-headless`（`8b0e751862d9`）清空构建目录重建，`verify-product-image` 及 `--check-data-disk` 通过。ROOTFS 2,785,280 B / 11 项、manifest 6 行；归档无 `bin/berry-verify`，bsh 无两个装卸命令和门控变量，变体文件已清。OVMF `berry.x86-headless-product.v16` 与 `--verify --image` 通过：`tokens=2 pcs=389 run_line=92 spawn_windows=25 new_session_pcs=4`，镜像 `8d49fd4e17e0…`。未对旧提交构建物作整镜字节比较。
- `just smoke-x86` 7/7；BerryDump 两次冷构建 `cmp`、OVMF 诊断、EFI handoff 窗口与无 VGA 通过。mini `--storage`（含存储冷靴及无串口写读，token `61cb0a2d70a1`）和 `--large` 均通过，原盘摘要分别保持 `d7ee4a90…`、`bcd8a878…`。
- `floor-check` 通过；本地 `check-bsh-x86.sh` 的 `--boot/--interactive/--exec/--multiapp/--sessions` 五模式、SATA、两种内存布局与离线复核、条件命令、`bsh_artifact.py pack` 和工件测试 5/5 通过。会话盘 `8eefb7ad…`、工件 manifest `24012558…`（`1ce1a5d1ffaa`）。
- 独立生产 `x86-desktop` 干净构建、`verify-product-image`、三种冒烟及对应 `--verify` 退出 0。三腿 `tier_wm/frame_present/client_frame/semtree/signature_refused=PASS`，`--no-enter`、`--negative-debug` 的 `bounded_teardown=PASS`，后者 `debug_gate_negative=PASS`。普通腿 PS/2 字节延后到 bsh 形成 `becho`，该腿 `bounded_teardown=NOT_PROVEN`；三腿 `input_bridge` 和桌面整体仍 `NOT_PROVEN`，未把有界探针当作稳态或崩溃回滚。
- GNU `cargo check`（bsh lib、berry-verify）和 musl 签名形检查通过。bsh 宿主 94/94（含发布四写逐点注错、回滚与清零失败）、berry-verify 18/18、berry-pkgtx 16/16、CLI 1/1、`bsh_channel` 13/13。公共门：docs-audit 73/73，轮次 81，文档引用与变异、自检接线 294/294、GUI 9/9 + edge 8/8、Rust 接线 138+2 豁免、命名 247 包 / 21 bin + 56 变异、可写全局 162、产品派发 13/13、libc 869、工作区锁 95（普通与 offline）、ABI 49、wire 87 ops、x86 静态门 + 35 变异、层工具及烟测自检、Python 语法、三配方 `bash -n`、`just --dry-run test-host` 和 `git diff --check` 通过。

**边界**：只覆盖未启动层的专用数据盘。运行中 GUI drain/stop、动态装载、掉电恢复和生产授权 `NOT_PROVEN`；ARM64、实机、VMware、VirtualBox `NOT_RUN`（本轮为 x86 OVMF 仿真）。全量 `just test-host`、远端 CI `NOT_RUN`（运行本地指定门与 CI 对应腿）；未改 `svcmgr`，不触发其 ARM64 预算门。
